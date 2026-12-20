"""#327 OCR engine comparison runner.

Runs 4 engines (Tesseract / RapidOCR / Indra / PaddleOCR) over:
  - synthetic samples from #322 (13 PNGs + manifest) -> full hard-gate metrics
  - real samples from CJK OCR Benchmark (11 scans) -> char_acc + line_recall only
OneOCR: unavail able on Linux -> recorded as 未出 (per #327 spec).

Each engine runs in its own subprocess via engine_worker.py (--out-file to
avoid engine stdout chatter). Scoring uses score.py, byte-for-byte口径 with
#322 (verified by golden_test.py). Synthetic and real reported SEPARATELY.

Usage:
  python3 scripts/ocr-compare/compare.py [--engines tesseract,rapidocr,indra,paddleocr]
                                          [--limit N] [--out DIR]
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from score import char_accuracy, line_recall, similarity, norm  # noqa: E402

GOLDEN = "/mnt/d/tmp/rstxt-ocr-samples"  # synthetic samples + manifest (from #322)
REAL_EXTRA = "/tmp/rstxt-ocr-real/extra"  # converted real scans
VENV_PY = "/home/inner/work/rsTxtSearcher/.venv-ocr/bin/python"
TESS_EXE = "/home/inner/.local/tesseract/usr/bin/tesseract"
TESSDATA = "/home/inner/.local/tesseract/usr/share/tesseract-ocr/5/tessdata"

ENGINE_PY = {
    "tesseract": sys.executable,   # stdlib-only worker
    "rapidocr": VENV_PY,
    "indra": VENV_PY,
    "paddleocr": VENV_PY,
    "oneocr": sys.executable,
}

GATES = {
    "zh_screenshot": 0.95,
    "vertical": 0.80,
    "table_recall": 0.90,
    "lowcontrast": 0.80,
    "latency_ms": 2000.0,
}


def load_synthetic() -> list[dict]:
    with open(os.path.join(GOLDEN, "manifest.json"), "r", encoding="utf-8") as fh:
        samples = json.load(fh)
    out = []
    for s in samples:
        out.append({
            "id": s["id"], "cls": s["cls"], "group": "synthetic",
            "image": os.path.join(GOLDEN, s["image"]),
            "text": s["text"], "lines": s.get("lines", []),
            "columns": s.get("columns", []),
            "cells": s.get("cells", []), "grid": s.get("grid"),
        })
    return out


def load_real() -> list[dict]:
    out = []
    if not os.path.isdir(REAL_EXTRA):
        return out
    for name in sorted(os.listdir(REAL_EXTRA)):
        if not name.endswith(".png"):
            continue
        txt = os.path.join(REAL_EXTRA, name[:-4] + ".txt")
        if not os.path.exists(txt):
            continue
        with open(txt, "r", encoding="utf-8") as fh:
            lines = [ln.strip() for ln in fh.read().splitlines() if ln.strip()]
        if not lines:
            continue
        out.append({
            "id": "real_" + name[:-4], "cls": "extra", "group": "real",
            "image": os.path.join(REAL_EXTRA, name),
            "text": "".join(lines), "lines": lines,
        })
    return out


def run_engine(engine: str, sample: dict) -> dict:
    out_file = tempfile.mktemp(prefix="ocr_", suffix=".json")
    cmd = [
        ENGINE_PY.get(engine, sys.executable),
        os.path.join(HERE, "engine_worker.py"),
        "--engine", engine, "--image", sample["image"], "--out-file", out_file,
    ]
    if engine == "tesseract":
        cmd += ["--exe", TESS_EXE, "--tessdata", TESSDATA,
                "--langs", "chi_sim+chi_sim_vert+eng"]
    try:
        subprocess.run(cmd, capture_output=True, text=True, timeout=180)
    except subprocess.TimeoutExpired:
        return {"ok": False, "error": "timeout", "words": [], "lines": [],
                "text": "", "latency_ms": 180000.0}
    try:
        with open(out_file, "r", encoding="utf-8") as fh:
            result = json.load(fh)
    except (FileNotFoundError, json.JSONDecodeError) as e:
        result = {"ok": False, "error": f"worker output: {e}", "words": [],
                  "lines": [], "text": "", "latency_ms": 0.0}
    finally:
        if os.path.exists(out_file):
            os.remove(out_file)
    return result


def score_sample(sample: dict, result: dict) -> dict:
    if not result.get("ok"):
        return {"char_acc": None, "line_recall": None, "cell_recall": None,
                "straddle_words": None, "status": "未出/运行错误",
                "error": result.get("error", "")}
    hyp_lines = result.get("lines", [])
    words = result.get("words", [])
    out: dict = {
        "char_acc": char_accuracy(sample["text"], result.get("text", "")),
        "word_count": len(words),
        "latency_ms": round(result.get("latency_ms", 0.0), 1),
        "status": "ok",
    }
    cls = sample["cls"]
    if cls == "extra":
        # real samples: char_acc + line_recall only (per #326 ruling)
        out["line_recall"] = line_recall(sample["lines"], hyp_lines)["line_recall"]
    elif cls == "table":
        out["cell_recall"] = table_cell_recall(sample, words)
        out["straddle_words"] = table_straddle(sample, words)
    elif cls == "vertical":
        out["vertical_order"] = vertical_order(sample, result.get("text", ""))
        out["line_recall"] = line_recall(sample["lines"], hyp_lines)["line_recall"]
    else:
        out["line_recall"] = line_recall(sample["lines"], hyp_lines)["line_recall"]
    return out


def vertical_order(sample: dict, hyp_text: str) -> float | None:
    """Port of harness Measure-VerticalOrder (right-to-left column order)."""
    columns = sample.get("columns") or []
    if not columns:
        return None
    hyp_norm = norm(hyp_text)
    first_pos: list[int] = []
    col_ok: list[bool] = []
    for col in columns:
        last = -1
        ok = True
        first = -1
        for ch in col:
            idx = hyp_norm.find(ch, max(0, last + 1))
            if idx < 0:
                ok = False
                break
            if first < 0:
                first = idx
            last = idx
        first_pos.append(first)
        col_ok.append(ok)
    order_ok = 0
    for i in range(len(columns)):
        ok = col_ok[i]
        if i == 0:
            if first_pos[i] < 0:
                ok = False
        elif ok and (first_pos[i] < 0 or first_pos[i - 1] < 0
                     or first_pos[i] <= first_pos[i - 1]):
            ok = False
        if ok:
            order_ok += 1
    return order_ok / float(len(columns))


def table_cell_recall(sample: dict, words: list[dict]) -> float | None:
    """Table cell recall via bbox center inside cell rect (matches PS口径)."""
    cells = sample.get("cells") or []
    grid = sample.get("grid") or {}
    if not cells or not grid:
        return None
    # harness field names: grid.xLines / grid.yLines
    xs = grid.get("xLines") or []
    ys = grid.get("yLines") or []
    if len(xs) < 2 or len(ys) < 2:
        return None
    hit = 0
    total = 0
    for r in range(len(ys) - 1):
        for c in range(len(xs) - 1):
            try:
                want = cells[r][c]
            except (IndexError, TypeError):
                continue
            total += 1
            x0, x1, y0, y1 = xs[c], xs[c + 1], ys[r], ys[r + 1]
            inside = []
            for w in words:
                cx = w["left"] + w["width"] / 2.0
                cy = w["top"] + w["height"] / 2.0
                if x0 < cx < x1 and y0 < cy < y1:  # strict, matches PS口径
                    inside.append(w["text"])
            got = norm(" ".join(inside))
            if got == norm(str(want)):
                hit += 1
    return (hit / total) if total else None


def table_straddle(sample: dict, words: list[dict]) -> int | None:
    grid = sample.get("grid") or {}
    xs = grid.get("xLines") or []
    if len(xs) < 3:
        return None
    inner = xs[1:-1]
    count = 0
    for w in words:
        # Grid lines come back from Tesseract as whitespace-only level=5 words
        # spanning the whole table; they are not merged cell text (#328).
        if not str(w.get("text", "")).strip():
            continue
        left, right = w["left"], w["left"] + w["width"]
        for gx in inner:
            if left < gx - 3 and right > gx + 3:
                count += 1
                break
    return count


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--engines", default="tesseract,rapidocr,indra,paddleocr")
    ap.add_argument("--limit", type=int, default=0, help="limit samples per group (0=all)")
    ap.add_argument("--out", default="/tmp/rstxt-ocr-real/results")
    args = ap.parse_args()

    engines = [e.strip() for e in args.engines.split(",") if e.strip()]
    synthetic = load_synthetic()
    real = load_real()
    if args.limit:
        synthetic = synthetic[: args.limit]
        real = real[: args.limit]
    os.makedirs(args.out, exist_ok=True)

    print(f"engines: {engines}")
    print(f"synthetic: {len(synthetic)} samples, real: {len(real)} samples")

    all_results: dict = {"engines": engines, "gates": GATES, "per_engine": {}}
    for eng in engines:
        print(f"\n=== engine: {eng} ===")
        rows = []
        for group, samples in (("synthetic", synthetic), ("real", real)):
            for s in samples:
                t0 = time.perf_counter()
                result = run_engine(eng, s)
                scored = score_sample(s, result)
                scored.update({
                    "id": s["id"], "cls": s["cls"], "group": group,
                    "image": s["image"],
                })
                # keep raw engine output so scoring can be recomputed without
                # re-running the engine (e.g. after a metric fix)
                scored["raw"] = {
                    "text": result.get("text", ""),
                    "lines": result.get("lines", []),
                    "words": result.get("words", []),
                }
                rows.append(scored)
                elapsed = time.perf_counter() - t0
                acc = scored.get("char_acc")
                print(f"  [{group}] {s['id']}: "
                      f"acc={acc:.4f}" if acc is not None else
                      f"  [{group}] {s['id']}: acc=NA", end="")
                print(f" status={scored['status']} wall={elapsed:.1f}s")
        all_results["per_engine"][eng] = rows

    out_json = os.path.join(args.out, "comparison-results.json")
    with open(out_json, "w", encoding="utf-8") as fh:
        json.dump(all_results, fh, ensure_ascii=False, indent=2)
    print(f"\nwrote {out_json}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
