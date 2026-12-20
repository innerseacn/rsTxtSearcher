#!/usr/bin/env python3
"""Recompute #327 table straddle counts with the #328 fixed 口径."""
import argparse, json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from compare import table_straddle

ap = argparse.ArgumentParser()
ap.add_argument("--results", default="/tmp/rstxt-ocr-real/results/comparison-results.json")
ap.add_argument("--manifest", default="/mnt/d/tmp/rstxt-ocr-samples/manifest.json")
ap.add_argument("--out", default="")
args = ap.parse_args()

grids = {s["id"]: s.get("grid") for s in json.load(open(args.manifest, encoding="utf-8"))}
data = json.load(open(args.results, encoding="utf-8"))
for eng, rows in data["per_engine"].items():
    for r in rows:
        if r.get("cls") != "table":
            continue
        old = r.get("straddle_words")
        r["straddle_words"] = table_straddle(
            {"grid": grids[r["id"]]}, r.get("raw", {}).get("words", [])
        )
        print(f"{eng} {r['id']}: {old} -> {r['straddle_words']}")
out = args.out or args.results
json.dump(data, open(out, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
print("wrote", out)
