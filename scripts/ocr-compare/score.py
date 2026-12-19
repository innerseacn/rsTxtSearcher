"""Scoring library for OCR engine comparison (issue #327).

Ported 1:1 from scripts/run-ocr-quality-spike.ps1 so the comparison uses the
exact same口径 (metric definitions) as #322. Verified by golden_test.py against
#322's spike-results.json + the original TSV outputs -- see that file.

Key口径 (must not drift):
  norm(s)  = remove ALL whitespace, keep every other char (full/half-width
             punctuation is NOT folded, case is NOT folded).
  char_acc = 1 - Levenshtein(norm(ref), norm(hyp)) / len(norm(ref))
  line_recall = fraction of GT lines whose best similarity to any hyp line >= 0.8
  word-level TSV rows are level=5 only; lines are grouped by block/par/line
  in first-seen order, joined with a space; full text = lines joined with a space.
"""

from __future__ import annotations

import re
from dataclasses import dataclass


def norm(s: str | None) -> str:
    """Remove all whitespace; keep every other character verbatim."""
    if s is None:
        return ""
    return re.sub(r"\s", "", s)


def levenshtein(a: str, b: str) -> int:
    """Character-level Levenshtein distance (Unicode code points)."""
    n, m = len(a), len(b)
    if n == 0:
        return m
    if m == 0:
        return n
    prev = list(range(m + 1))
    cur = [0] * (m + 1)
    for i in range(1, n + 1):
        cur[0] = i
        ca = a[i - 1]
        for j in range(1, m + 1):
            cost = 0 if ca == b[j - 1] else 1
            v = prev[j - 1] + cost
            d = prev[j] + 1
            if d < v:
                v = d
            ins = cur[j - 1] + 1
            if ins < v:
                v = ins
            cur[j] = v
        prev, cur = cur, prev
    return prev[m]


def similarity(ref_norm: str, hyp_norm: str) -> float | None:
    if len(ref_norm) == 0:
        return None
    return 1.0 - (levenshtein(ref_norm, hyp_norm) / float(len(ref_norm)))


def char_accuracy(ref: str, hyp: str) -> float | None:
    return similarity(norm(ref), norm(hyp))


@dataclass
class Word:
    block: int
    par: int
    line: int
    word: int
    left: int
    top: int
    width: int
    height: int
    conf: float
    text: str


def parse_tsv(path: str) -> list[Word]:
    """Read Tesseract TSV; keep only level=5 word rows."""
    words: list[Word] = []
    try:
        with open(path, "r", encoding="utf-8") as fh:
            for raw in fh:
                line = raw.rstrip("\n").rstrip("\r")
                if not line.strip():
                    continue
                f = line.split("\t")
                if len(f) < 12 or f[0] != "5":
                    continue
                try:
                    words.append(
                        Word(
                            block=int(f[2]), par=int(f[3]), line=int(f[4]),
                            word=int(f[5]), left=int(f[6]), top=int(f[7]),
                            width=int(f[8]), height=int(f[9]),
                            conf=float(f[10]), text=f[11],
                        )
                    )
                except (ValueError, IndexError):
                    continue
    except FileNotFoundError:
        return []
    return words


def tsv_lines(words: list[Word]) -> list[str]:
    """Group words by (block,par,line) in first-seen order, join with space."""
    order: list[str] = []
    groups: dict[str, list[str]] = {}
    for w in words:
        k = f"{w.block}/{w.par}/{w.line}"
        if k not in groups:
            groups[k] = []
            order.append(k)
        groups[k].append(w.text)
    return [" ".join(groups[k]) for k in order]


def tsv_text(words: list[Word]) -> str:
    return " ".join(tsv_lines(words))


def line_recall(gt_lines: list[str], hyp_lines: list[str]) -> dict:
    """Fraction of GT lines whose best similarity to any hyp line >= 0.8."""
    hits = 0
    ratios: list[float] = []
    for want in gt_lines:
        wn = norm(want)
        if len(wn) == 0:
            continue
        best = 0.0
        for hyp in hyp_lines:
            r = similarity(wn, norm(hyp))
            if r is not None and r > best:
                best = r
        ratios.append(best)
        if best >= 0.8:
            hits += 1
    total = len(ratios)
    return {
        "line_recall": (hits / float(total)) if total > 0 else None,
        "line_mean_ratio": (sum(ratios) / total) if total > 0 else None,
        "lines_total": total,
        "lines_hit": hits,
    }


def score_from_tsv(gt_text: str, gt_lines: list[str], tsv_path: str) -> dict:
    """Score one sample from a Tesseract-style TSV file."""
    words = parse_tsv(tsv_path)
    hyp_lines = tsv_lines(words)
    hyp_text = tsv_text(words)
    out: dict = {
        "char_acc": char_accuracy(gt_text, hyp_text),
        "word_count": len(words),
        "line_recall": line_recall(gt_lines, hyp_lines)["line_recall"],
    }
    conf = [w.conf for w in words if w.conf >= 0]
    out["conf_mean"] = (sum(conf) / len(conf)) if conf else None
    return out
