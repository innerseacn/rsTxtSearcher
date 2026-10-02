#!/usr/bin/env python3
"""Deterministic PDF fixture generator for rsTxtSearcher.

Lives in `scripts/` (tooling) rather than next to its output: the corpus
directory holds data only, so this file never lands in the scan root and
never pollutes a search of its own fixture text.

Emits small, hand-built PDF 1.7 files that exercise the extraction paths the
parsers crate has to get right. Output is byte-stable: no timestamps, fixed
object ids, fixed stream lengths, so regenerating produces an identical file
and `git diff` stays meaningful.

    python3 scripts/generate-pdf-fixtures.py

Generated files:

  latin_plain.pdf      Standard-14 Helvetica, WinAnsiEncoding. The easy case.
  cjk_tounicode.pdf    Type0 /UniGB-UCS2-H CID font WITH a /ToUnicode CMap.
  cjk_predefined.pdf   Type0 /UniGB-UCS2-H CID font WITHOUT /ToUnicode.
                       This is the acid test: the only way to recover the
                       characters is a predefined Adobe CJK CMap table.
  twopage.pdf          Two pages, used for the page-concatenation contract.
  image_only.pdf       One page with a filled rectangle and no text at all
                       (stands in for a scanned document).
"""

import pathlib
import zlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "fixtures" / "corpus" / "pdf"


def esc_name(text):
    """Latin text for a literal PDF string."""
    return text.replace("\\", r"\\").replace("(", r"\(").replace(")", r"\)")


def utf16_hex(text):
    """CJK text as a hex string of UCS-2 big-endian code units."""
    return "".join(f"{u:04X}" for u in
                   (ord(c) if ord(c) < 0x10000 else ord(c) - 0x10000 for c in text))


def objects_to_pdf(objects, root=1):
    """Assemble numbered objects (1-based dict) into a complete PDF file."""
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = {}
    for num, body in objects.items():
        offsets[num] = len(out)
        out += f"{num} 0 obj\n".encode()
        out += body if isinstance(body, bytes) else body.encode("latin-1")
        out += b"\nendobj\n"

    xref_at = len(out)
    highest = max(objects)
    out += f"xref\n0 {highest + 1}\n".encode()
    out += b"0000000000 65535 f \n"
    for num in range(1, highest + 1):
        out += f"{offsets[num]:010d} 00000 n \n".encode()
    out += (
        f"trailer\n<< /Size {highest + 1} /Root {root} 0 R "
        f"/ID [<0123456789ABCDEF0123456789ABCDEF> "
        f"<0123456789ABCDEF0123456789ABCDEF>] >>\n"
        f"startxref\n{xref_at}\n%%EOF\n"
    ).encode()
    return bytes(out)


def simple_doc(pages, font_obj):
    """A catalog/pages tree whose page objects all reference `font_obj`."""
    page_nums = sorted(pages)
    objects = {}
    kid_refs = " ".join(f"{n} 0 R" for n in page_nums)
    objects[1] = f"<< /Type /Catalog /Pages 2 0 R >>"
    objects[2] = f"<< /Type /Pages /Kids [{kid_refs}] /Count {len(page_nums)} >>"
    return objects


def latin_font(num):
    return {
        num: (
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica "
            "/Encoding /WinAnsiEncoding >>"
        )
    }


def cjk_font(nums, with_tounicode):
    """Type0 font over a non-embedded Adobe-GB1 CIDFontType0 descendant.

    With `with_tounicode=False` the extractor has nothing but the predefined
    /UniGB-UCS2-H encoding to work from, which is the point of the fixture.
    """
    top, descendant, descriptor = nums
    objs = {
        top: (
            "<< /Type /Font /Subtype /Type0 /BaseFont /STSong-Light "
            f"/Encoding /UniGB-UCS2-H /DescendantFonts [{descendant} 0 R] "
            + (f"/ToUnicode {descriptor + 1} 0 R " if with_tounicode else "")
            + ">>"
        ),
        descendant: (
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /STSong-Light "
            "/CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 2 >> "
            f"/FontDescriptor {descriptor} 0 R /DW 1000 >>"
        ),
        descriptor: (
            "<< /Type /FontDescriptor /FontName /STSong-Light /Flags 4 "
            "/FontBBox [-25 -254 1000 880] /ItalicAngle 0 /Ascent 880 "
            "/Descent -254 /CapHeight 880 /StemV 58 >>"
        ),
    }
    return objs


def tounicode_cmap(text, num):
    """A /ToUnicode CMap that maps each UCS-2 code unit to itself."""
    codes = sorted({ord(c) for c in text})
    entries = "".join(f"<{c:04X}> <{c:04X}>\n" for c in codes)
    body = f"""/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
/CMapName /Adobe-Identity-UCS def
/CMapType 2 def
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
{len(codes)} beginbfchar
{entries}endbfchar
endcmap
CMapName currentdict /CMap defineresource pop
end
end"""
    compressed = zlib.compress(body.encode("latin-1"), 9)
    return num, (
        "<< /Length "
        + str(len(compressed))
        + " /Filter /FlateDecode >>\nstream\n"
    ).encode("latin-1") + compressed + b"\nendstream"


def content_stream(lines, latin):
    """A content stream drawing each line of `lines` down the page."""
    parts = ["BT"]
    for i, line in enumerate(lines):
        y = 780 - i * 24
        parts.append("/F1 12 Tf")
        parts.append(f"1 0 0 1 72 {y} Tm")
        if latin:
            parts.append(f"({esc_name(line)}) Tj")
        else:
            parts.append(f"<{utf16_hex(line)}> Tj")
    parts.append("ET")
    return "\n".join(parts).encode("latin-1")


def build(path, objects):
    OUT.mkdir(parents=True, exist_ok=True)
    path.write_bytes(objects_to_pdf(objects))
    print(f"wrote {path.name} ({path.stat().st_size} bytes)")


def make_latin():
    text = ["Hello rsTxtSearcher", "PDF indexing corpus, latin only."]
    stream = content_stream(text, latin=True)
    objects = simple_doc({3: None}, 5)
    objects[3] = (
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
        "/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
    )
    objects[4] = (
        f"<< /Length {len(stream)} >>\nstream\n".encode("latin-1")
        + stream
        + b"\nendstream"
    )
    objects.update(latin_font(5))
    build(OUT / "latin_plain.pdf", objects)


def make_cjk(name, with_tounicode):
    text = ["全文搜索引擎原理", "北京地铁四号线贯通"]
    stream = content_stream(text, latin=False)
    objects = simple_doc({3: None}, 5)
    objects[3] = (
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
        "/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
    )
    objects[4] = (
        f"<< /Length {len(stream)} >>\nstream\n".encode("latin-1")
        + stream
        + b"\nendstream"
    )
    objects.update(cjk_font((5, 6, 7), with_tounicode))
    if with_tounicode:
        num, body = tounicode_cmap("".join(text), 8)
        objects[num] = body
    build(OUT / name, objects)


def make_twopage():
    p1 = ["First page marker"]
    p2 = ["Second page marker", "tail line on page two"]
    objects = simple_doc({3: None, 6: None}, 5)
    objects[3] = (
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
        "/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
    )
    objects[6] = (
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
        "/Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>"
    )
    for obj_num, lines in ((4, p1), (7, p2)):
        stream = content_stream(lines, latin=True)
        objects[obj_num] = (
            f"<< /Length {len(stream)} >>\nstream\n".encode("latin-1")
            + stream
            + b"\nendstream"
        )
    objects.update(latin_font(5))
    build(OUT / "twopage.pdf", objects)


def make_image_only():
    # A filled grey rectangle: a page with no text-showing operator at all.
    stream = b"0.5 g\n72 700 400 60 re\nf\n"
    objects = simple_doc({3: None}, 5)
    objects[3] = (
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
        "/Resources << >> /Contents 4 0 R >>"
    )
    objects[4] = (
        f"<< /Length {len(stream)} >>\nstream\n".encode("latin-1")
        + stream
        + b"\nendstream"
    )
    build(OUT / "image_only.pdf", objects)


def make_many_pages(count=40):
    """Many small pages: gives the timeout guard something slow enough to bite."""
    objects = {}
    page_nums = list(range(3, 3 + count))
    stream_nums = [n + count for n in page_nums]
    kids = " ".join(f"{n} 0 R" for n in page_nums)
    objects[1] = "<< /Type /Catalog /Pages 2 0 R >>"
    objects[2] = f"<< /Type /Pages /Kids [{kids}] /Count {count} >>"
    font_num = stream_nums[-1] + 1
    for page_num, stream_num, i in zip(page_nums, stream_nums, range(count)):
        objects[page_num] = (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] "
            f"/Resources << /Font << /F1 {font_num} 0 R >> >> "
            f"/Contents {stream_num} 0 R >>"
        )
        stream = content_stream([f"page {i} marker"], latin=True)
        objects[stream_num] = (
            f"<< /Length {len(stream)} >>\nstream\n".encode("latin-1")
            + stream
            + b"\nendstream"
        )
    objects.update(latin_font(font_num))
    build(OUT / "many_pages.pdf", objects)


if __name__ == "__main__":
    make_latin()
    make_cjk("cjk_tounicode.pdf", with_tounicode=True)
    make_cjk("cjk_predefined.pdf", with_tounicode=False)
    make_twopage()
    make_image_only()
    make_many_pages()
