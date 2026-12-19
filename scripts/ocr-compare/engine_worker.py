"""OCR engine adapter: run ONE engine on ONE image, emit unified JSON to stdout.

Invoked as a subprocess by compare.py so each engine can run in its own
interpreter/venv and heavy deps (cv2/paddle/onnxruntime) never clash in one
process. Every adapter outputs the SAME schema:

  {"ok": bool, "engine": str, "text": str, "lines": [str],
   "words": [{"text","conf","left","top","width","height"}],      # when available
   "latency_ms": float, "error": str|null, "unavailable": bool}

OneOCR has no Linux path -> returns ok=false, unavailable=true (未出).
"""

from __future__ import annotations

import argparse
import json
import sys
import time


def emit(obj: dict, out_file: str = "") -> None:
    # Some engines (PaddleOCR) print chatter to stdout, so JSON on stdout can
    # be corrupted. Prefer writing to a dedicated file when --out-file is given.
    payload = json.dumps(obj, ensure_ascii=False)
    if out_file:
        with open(out_file, "w", encoding="utf-8") as fh:
            fh.write(payload)
    else:
        sys.stdout.write(payload)
        sys.stdout.flush()


def words_to_lines(words: list[dict]) -> list[str]:
    """Group words by (block,par,line) in first-seen order (matches PS口径)."""
    order: list[str] = []
    groups: dict[str, list[str]] = {}
    for w in words:
        k = f"{w.get('block', 0)}/{w.get('par', 0)}/{w.get('line', 0)}"
        if k not in groups:
            groups[k] = []
            order.append(k)
        groups[k].append(w["text"])
    return [" ".join(groups[k]) for k in order]


def run_tesseract(image: str, exe: str, tessdata: str, langs: str) -> dict:
    import subprocess
    import tempfile
    import os
    out_base = tempfile.mktemp(prefix="tess_", suffix="")
    tsv_path = out_base + ".tsv"
    cmd = [exe, image, out_base, "-l", langs, "--tessdata-dir", tessdata, "--psm", "3", "tsv"]
    env = os.environ.copy()
    env["TESSDATA_PREFIX"] = tessdata
    env["LD_LIBRARY_PATH"] = (
        "/home/inner/.local/tesseract/usr/lib/x86_64-linux-gnu:"
        + env.get("LD_LIBRARY_PATH", "")
    )
    t0 = time.perf_counter()
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env)
    dt = (time.perf_counter() - t0) * 1000.0
    if proc.returncode != 0 or not os.path.exists(tsv_path):
        return {"ok": False, "error": f"exit={proc.returncode} {proc.stderr[:200]}",
                "latency_ms": dt, "words": [], "lines": [], "text": ""}
    words = []
    with open(tsv_path, "r", encoding="utf-8") as fh:
        for raw in fh:
            f = raw.rstrip("\n").rstrip("\r").split("\t")
            if len(f) < 12 or f[0] != "5":
                continue
            try:
                words.append({
                    "block": int(f[2]), "par": int(f[3]), "line": int(f[4]),
                    "word": int(f[5]), "left": int(f[6]), "top": int(f[7]),
                    "width": int(f[8]), "height": int(f[9]),
                    "conf": float(f[10]), "text": f[11],
                })
            except (ValueError, IndexError):
                continue
    lines = words_to_lines(words)
    return {"ok": True, "words": words, "lines": lines,
            "text": " ".join(lines), "latency_ms": dt, "error": None}


def run_rapidocr(image: str) -> dict:
    from rapidocr import RapidOCR
    engine = RapidOCR()
    t0 = time.perf_counter()
    result = engine(image)
    dt = (time.perf_counter() - t0) * 1000.0
    # result: (boxes, texts, scores) or None; newer API returns RapidOCRResult
    boxes, texts, scores = None, None, None
    if result is None:
        return {"ok": True, "words": [], "lines": [], "text": "",
                "latency_ms": dt, "error": None}
    if isinstance(result, tuple):
        boxes, texts, scores = result[0], result[1], result[2]
    else:
        boxes = getattr(result, "boxes", None)
        texts = getattr(result, "txts", None)
        scores = getattr(result, "scores", None)
    words = []
    n = len(texts) if texts is not None else 0
    for i in range(n):
        box = boxes[i] if boxes is not None else None
        left = top = width = height = 0
        if box is not None and len(box) >= 4:
            xs = [float(p[0]) for p in box]
            ys = [float(p[1]) for p in box]
            left, top = int(min(xs)), int(min(ys))
            width, height = int(max(xs) - left), int(max(ys) - top)
        words.append({
            "block": 0, "par": 0, "line": i, "word": i,
            "left": left, "top": top, "width": width, "height": height,
            "conf": float(scores[i]) if scores is not None else -1.0,
            "text": str(texts[i]),
        })
    lines = [w["text"] for w in words]
    return {"ok": True, "words": words, "lines": lines,
            "text": " ".join(lines), "latency_ms": dt, "error": None}


def run_indra(image: str, model_dir: str | None) -> dict:
    import indra_ocr
    kwargs = {"threads": 4}
    if model_dir:
        kwargs["model_dir"] = model_dir
    conv = indra_ocr.load(**kwargs)
    t0 = time.perf_counter()
    lines: list[str] = []
    words: list[dict] = []
    for tup in conv.convert(image):
        # convert() yields (page_index, Page) tuples; the Page is element 1.
        # Only process the FIRST page, and use Markdown OR lines (never both,
        # or text is duplicated and char_acc collapses to 0).
        page = tup[1] if isinstance(tup, tuple) and len(tup) == 2 else tup
        md = getattr(page, "markdown", None)
        if md and md.strip():
            import re as _re
            for ln in md.splitlines():
                # strip markdown/HTML markup that is not OCR text
                ln = _re.sub(r"<[^>]+>", "", ln)          # HTML tags
                ln = _re.sub(r"^#{1,6}\s*", "", ln)        # headings
                ln = _re.sub(r"^\s*[-*]\s+", "", ln)       # list bullets
                ln = ln.strip()
                if ln:
                    lines.append(ln)
        else:
            page_lines = getattr(page, "lines", None)
            if page_lines:
                for ln in page_lines:
                    txt = getattr(ln, "text", None)
                    if txt:
                        lines.append(txt)
                    bbox = getattr(ln, "bbox", None)
                    conf = getattr(ln, "confidence", None)
                    if bbox is not None:
                        try:
                            x0, y0 = bbox[0], bbox[1]
                            x1 = max(p[0] for p in bbox)
                            y1 = max(p[1] for p in bbox)
                            words.append({
                                "block": 0, "par": 0, "line": len(words), "word": 0,
                                "left": int(x0), "top": int(y0),
                                "width": int(x1 - x0), "height": int(y1 - y0),
                                "conf": float(conf) if conf is not None else -1.0,
                                "text": str(txt),
                            })
                        except (TypeError, ValueError, IndexError):
                            pass
        break  # one image -> one page only
    dt = (time.perf_counter() - t0) * 1000.0
    if not lines and not words:
        return {"ok": True, "words": [], "lines": [], "text": "",
                "latency_ms": dt, "error": "no text extracted"}
    if not lines:
        lines = [w["text"] for w in words]
    return {"ok": True, "words": words, "lines": lines,
            "text": " ".join(lines), "latency_ms": dt, "error": None}


def run_paddleocr(image: str) -> dict:
    from paddleocr import PaddleOCR
    ocr = PaddleOCR(
        use_doc_orientation_classify=False,
        use_doc_unwarping=False,
        use_textline_orientation=False,
    )
    t0 = time.perf_counter()
    results = ocr.predict(image)
    dt = (time.perf_counter() - t0) * 1000.0
    words: list[dict] = []
    lines: list[str] = []
    for res in results or []:
        # avoid `ndarray or []` (ambiguous truth value on numpy arrays)
        texts = res.get("rec_texts", [])
        scores = res.get("rec_scores", [])
        boxes = res.get("rec_boxes", [])
        if texts is None:
            texts = []
        if scores is None:
            scores = []
        if boxes is None:
            boxes = []
        for i, txt in enumerate(texts):
            # rec_boxes is an ndarray of [x1,y1,x2,y2] rows; avoid `is not None`
            # on numpy arrays (ambiguous truth value).
            box = boxes[i] if i < len(boxes) else None
            left = top = width = height = 0
            if box is not None:
                try:
                    vals = [float(v) for v in box]
                    if len(vals) >= 4:
                        left, top = int(vals[0]), int(vals[1])
                        width, height = int(vals[2] - vals[0]), int(vals[3] - vals[1])
                except (TypeError, ValueError):
                    pass
            words.append({
                "block": 0, "par": 0, "line": i, "word": i,
                "left": left, "top": top, "width": width, "height": height,
                "conf": float(scores[i]) if i < len(scores) else -1.0,
                "text": str(txt),
            })
        lines.extend([str(t) for t in texts])
    return {"ok": True, "words": words, "lines": lines,
            "text": " ".join(lines), "latency_ms": dt, "error": None}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--engine", required=True)
    ap.add_argument("--image", required=True)
    ap.add_argument("--exe", default="")
    ap.add_argument("--tessdata", default="")
    ap.add_argument("--langs", default="chi_sim+chi_sim_vert+eng")
    ap.add_argument("--model-dir", default="")
    ap.add_argument("--out-file", default="")
    args = ap.parse_args()

    try:
        if args.engine == "tesseract":
            out = run_tesseract(args.image, args.exe, args.tessdata, args.langs)
        elif args.engine == "rapidocr":
            out = run_rapidocr(args.image)
        elif args.engine == "indra":
            out = run_indra(args.image, args.model_dir or None)
        elif args.engine == "paddleocr":
            out = run_paddleocr(args.image)
        elif args.engine == "oneocr":
            out = {"ok": False, "unavailable": True,
                   "error": "OneOCR requires Windows 11 oneocr.dll; no Linux path (按票面记未出)",
                   "words": [], "lines": [], "text": "", "latency_ms": 0.0}
        else:
            out = {"ok": False, "error": f"unknown engine {args.engine}",
                   "words": [], "lines": [], "text": "", "latency_ms": 0.0}
        out["engine"] = args.engine
    except Exception as e:  # noqa: BLE001 - report as run error, never silent
        import traceback
        out = {"ok": False, "engine": args.engine, "error": f"{type(e).__name__}: {e}",
               "trace": traceback.format_exc(),
               "words": [], "lines": [], "text": "", "latency_ms": 0.0}
    emit(out, args.out_file)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
