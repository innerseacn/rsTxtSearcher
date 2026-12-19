"""Golden test: prove the Python scoring library matches #322's PowerShell口径.

Uses #322's saved spike-results.json + original TSV outputs (runs/{fast,best}/)
to re-score every sample with score.py and assert char_acc / line_recall match
the PowerShell-produced values. This is the hard evidence that the #327
comparison uses the SAME metric definitions as #322 -- not a verbal claim.

Source of golden data: D:\tmp\rstxt-ocr-samples\ (Windows, #322 real run),
read here via /mnt/d/tmp/rstxt-ocr-samples/.

Run:  python3 scripts/ocr-compare/golden_test.py
"""

from __future__ import annotations

import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from score import score_from_tsv  # noqa: E402

GOLDEN_DIR = "/mnt/d/tmp/rstxt-ocr-samples"
TOL = 1e-9


def main() -> int:
    p = os.path.join(GOLDEN_DIR, "spike-results.json")
    if not os.path.exists(p):
        print(f"SKIP: golden data not found at {p}")
        return 2
    with open(p, "r", encoding="utf-8") as fh:
        data = json.load(fh)
    samples = {s["id"]: s for s in data["samples"]}

    checked = 0
    fails: list[str] = []
    for tier in ("fast", "best"):
        for rec in data["tiers"][tier]["per_image"]:
            sid = rec["id"]
            s = samples.get(sid)
            if not s:
                fails.append(f"{tier}/{sid}: no GT sample")
                continue
            # three identical runs on a static image; use r1
            tsv = os.path.join(GOLDEN_DIR, "runs", tier, f"{sid}-r1.tsv")
            if not os.path.exists(tsv):
                fails.append(f"{tier}/{sid}: no TSV")
                continue
            got = score_from_tsv(s["text"], s["lines"], tsv)
            # harness's switch(cls): table class scores cell_recall/straddle
            # only, NOT line_recall (golden is None there). Other classes
            # score line_recall. So only compare line_recall where golden has it.
            keys = ["char_acc"] + (["line_recall"] if rec.get("line_recall") is not None else [])
            for key in keys:
                want = rec.get(key)
                have = got.get(key)
                if want is None and have is None:
                    continue
                if want is None or have is None or abs(float(want) - float(have)) > TOL:
                    fails.append(
                        f"{tier}/{sid}.{key}: golden={want} python={have}"
                    )
            # word_count is a structural check of TSV parsing
            if rec.get("word_count") != got.get("word_count"):
                fails.append(
                    f"{tier}/{sid}.word_count: "
                    f"golden={rec.get('word_count')} python={got.get('word_count')}"
                )
            checked += 1

    print(f"golden checks: {checked} samples x (char_acc, line_recall[non-table], word_count)")
    if fails:
        print(f"FAILED ({len(fails)}):")
        for f in fails[:40]:
            print("  " + f)
        return 1
    print("PASS: Python scoring library matches #322 PowerShell口径 exactly "
          f"(tol={TOL})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
